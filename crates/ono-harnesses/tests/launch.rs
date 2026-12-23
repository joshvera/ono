use ono_harnesses::{
    Agy, Claude, Codex, Conversation, HarnessAdapter, HarnessError, LaunchRequest, Pi,
    event::Effort,
};
use ono_rex::Launch;
use std::path::Path;

fn request(prompt: Option<&str>) -> LaunchRequest<'_> {
    LaunchRequest {
        cwd: Path::new("/work"),
        prompt,
        model: Some("m"),
        effort: None,
        conversation_id: None,
        config_dir: Path::new("/config"),
    }
}

fn conversation() -> Conversation {
    Conversation {
        id: "c1".into(),
        transcript: Some("/t/c1.jsonl".into()),
        model: Some("own".into()),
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

/// The arguments of a start and of a resume, both with a prompt.
fn both<A: HarnessAdapter>(
    adapter: &A,
    model: Option<&str>,
    effort: Option<Effort>,
) -> [String; 2] {
    let request = || LaunchRequest {
        model,
        effort,
        ..request(Some("hi"))
    };
    let start = adapter.launch(request()).unwrap();
    let resume = adapter.resume(request(), &conversation()).unwrap();
    [args(&start).join(" "), args(&resume).join(" ")]
}

#[test]
fn an_effort_follows_the_model_on_a_start_and_a_resume() {
    for (effort, word) in [
        (Effort::Low, "low"),
        (Effort::Medium, "medium"),
        (Effort::High, "high"),
        (Effort::Xhigh, "xhigh"),
        (Effort::Max, "max"),
    ] {
        assert_eq!(serde_json::to_value(effort).unwrap(), word);
        let codex = format!(r#"-c model_reasoning_effort="{word}""#);
        for (model, flag) in [(Some("m"), "--model m "), (None, "")] {
            assert_eq!(
                both(&Claude::default(), model, Some(effort)),
                [
                    format!("{flag}--effort {word} -- hi"),
                    format!("--resume c1 {flag}--effort {word} -- hi"),
                ]
            );
            assert_eq!(
                both(&Codex::default(), model, Some(effort)),
                [
                    format!("--no-daemon {flag}{codex} -- hi"),
                    // It would forget its own model.
                    format!(
                        "--no-daemon resume --model {} {codex} c1 -- hi",
                        model.unwrap_or("own")
                    ),
                ]
            );
            assert_eq!(
                both(&Agy::default(), model, Some(effort)),
                [
                    format!("{flag}--effort {word} --prompt-interactive hi"),
                    format!("{flag}--effort {word} --conversation c1 --prompt-interactive hi"),
                ]
            );
            assert_eq!(
                both(&Pi::default(), model, Some(effort)),
                [
                    format!("{flag}--thinking {word} -- hi"),
                    format!("{flag}--thinking {word} --session /t/c1.jsonl -- hi"),
                ]
            );
        }
    }
}

#[test]
fn codex_is_given_an_effort_for_an_old_conversation_only_with_a_model() {
    let unknown = Conversation {
        model: None,
        ..conversation()
    };
    let resume = |model, effort| {
        let request = LaunchRequest {
            model,
            effort,
            ..request(None)
        };
        Codex::default().resume(request, &unknown)
    };
    assert!(matches!(
        resume(None, Some(Effort::High)),
        Err(HarnessError::UnknownModel)
    ));
    assert!(resume(Some("m"), Some(Effort::High)).is_ok());
    assert_eq!(
        args(&resume(None, None).unwrap()),
        ["--no-daemon", "resume", "c1"]
    );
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
            model: None,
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
