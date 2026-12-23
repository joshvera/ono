use ono_harnesses::{
    Agy, Claude, Codex, Conversation, HarnessAdapter, HarnessError, LaunchRequest, Pi,
};
use ono_rex::Launch;
use std::path::Path;

fn request(prompt: Option<&str>) -> LaunchRequest<'_> {
    LaunchRequest {
        cwd: Path::new("/work"),
        prompt,
        model: Some("m"),
        conversation_id: None,
        config_dir: Path::new("/config"),
    }
}

fn conversation() -> Conversation {
    Conversation {
        id: "c1".into(),
        transcript: Some("/t/c1.jsonl".into()),
    }
}

fn args(launch: &Launch) -> Vec<&str> {
    assert_eq!(launch.cwd, Path::new("/work"));
    launch
        .args
        .iter()
        .map(|arg| arg.to_str().unwrap())
        .collect()
}

fn env(launch: &Launch) -> Vec<(&str, &str)> {
    launch
        .env
        .iter()
        .map(|(name, value)| (name.to_str().unwrap(), value.to_str().unwrap()))
        .collect()
}

#[test]
fn claude_takes_the_chosen_id_or_resumes() {
    let adapter = Claude::default();
    let launch = adapter
        .launch(LaunchRequest {
            conversation_id: Some("c0"),
            ..request(Some("-hi"))
        })
        .unwrap();
    assert_eq!(launch.program, "claude");
    assert_eq!(
        args(&launch),
        ["--session-id", "c0", "--model", "m", "--", "-hi"]
    );
    assert_eq!(env(&launch), [("CLAUDE_CONFIG_DIR", "/config")]);
    let launch = adapter.resume(request(None), &conversation()).unwrap();
    assert_eq!(args(&launch), ["--resume", "c1", "--model", "m"]);
}

#[test]
fn codex_never_uses_the_shared_daemon() {
    let adapter = Codex::default();
    let launch = adapter.launch(request(Some("resume"))).unwrap();
    assert_eq!(
        args(&launch),
        ["--no-daemon", "--model", "m", "--", "resume"]
    );
    assert_eq!(env(&launch), [("CODEX_HOME", "/config")]);
    let launch = adapter
        .resume(request(Some("hi")), &conversation())
        .unwrap();
    assert_eq!(
        args(&launch),
        ["--no-daemon", "resume", "--model", "m", "c1", "--", "hi"]
    );
}

#[test]
fn agy_runs_under_its_own_home() {
    let adapter = Agy::default();
    let launch = adapter.launch(request(Some("-hi"))).unwrap();
    assert_eq!(
        args(&launch),
        ["--model", "m", "--prompt-interactive", "-hi"]
    );
    assert_eq!(env(&launch), [("HOME", "/config")]);
    let launch = adapter.resume(request(None), &conversation()).unwrap();
    assert_eq!(args(&launch), ["--model", "m", "--conversation", "c1"]);
}

#[test]
fn pi_resumes_the_file_and_reads_no_prompt_as_one() {
    let adapter = Pi::default();
    let launch = adapter.launch(request(Some("@hi"))).unwrap();
    assert_eq!(args(&launch), ["--model", "m", "--", " @hi"]);
    assert_eq!(
        env(&launch),
        [
            ("HOME", "/config"),
            ("PI_CODING_AGENT_DIR", "/config/.pi/agent")
        ]
    );
    let launch = adapter
        .resume(request(Some("hi")), &conversation())
        .unwrap();
    assert_eq!(
        args(&launch),
        ["--model", "m", "--session", "/t/c1.jsonl", "--", "hi"]
    );
    let unsaved = Conversation {
        transcript: None,
        ..conversation()
    };
    let launch = adapter.resume(request(None), &unsaved).unwrap();
    assert_eq!(args(&launch), ["--model", "m", "--session", "c1"]);
}

#[test]
fn an_empty_prompt_is_no_prompt() {
    for prompt in [None, Some(""), Some(" \n")] {
        assert_eq!(
            args(&Claude::default().launch(request(prompt)).unwrap()),
            ["--model", "m"]
        );
        assert_eq!(
            args(&Agy::default().launch(request(prompt)).unwrap()),
            ["--model", "m"]
        );
    }
}

#[test]
fn an_id_that_cannot_be_honored_is_an_error() {
    let chosen = || LaunchRequest {
        conversation_id: Some("c0"),
        ..request(None)
    };
    for result in [
        Codex::default().launch(chosen()),
        Agy::default().launch(chosen()),
        Pi::default().launch(chosen()),
    ] {
        assert!(matches!(
            result,
            Err(HarnessError::ConversationIdNotSupported)
        ));
    }
    for id in ["", "--dangerously-skip-permissions", "a b"] {
        let flag = Conversation {
            id: id.into(),
            transcript: None,
        };
        for result in [
            Claude::default().resume(request(None), &flag),
            Codex::default().resume(request(None), &flag),
            Agy::default().resume(request(None), &flag),
            Pi::default().resume(request(None), &flag),
        ] {
            assert!(matches!(
                result,
                Err(HarnessError::InvalidConversationId(_))
            ));
        }
    }
}

#[test]
fn a_relative_configuration_directory_is_refused() {
    let relative = LaunchRequest {
        config_dir: Path::new("config"),
        ..request(None)
    };
    assert!(matches!(
        Claude::default().launch(relative),
        Err(HarnessError::ConfigDirNotAbsolute(_))
    ));
}
