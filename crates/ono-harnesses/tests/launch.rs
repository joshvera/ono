use ono_harnesses::{
    Agy, Claude, Codex, Conversation, HarnessAdapter, HarnessError, LaunchRequest, Pi,
    event::Effort,
};
use ono_rex::Launch;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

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
    old: &Conversation,
    model: Option<&str>,
    effort: Option<Effort>,
) -> [String; 2] {
    let request = || LaunchRequest {
        model,
        effort,
        ..request(Some("hi"))
    };
    let start = adapter.launch(request()).unwrap();
    let resume = adapter.resume(request(), old).unwrap();
    [args(&start).join(" "), args(&resume).join(" ")]
}

/// What Codex writes into a transcript for a turn, and for a change of the settings.
fn turn(model: &str) -> String {
    format!(
        r#"{{"ordinal":5,"type":"turn_context","payload":{{"turn_id":"t","model":"{model}"}}}}"#
    )
}
fn settings(conversation: &str, model: &str) -> String {
    format!(
        r#"{{"type":"event_msg","payload":{{"type":"thread_settings_applied","thread_id":"{conversation}","thread_settings":{{"model":"{model}"}}}}}}"#
    )
}
fn said(text: &str) -> String {
    format!(r#"{{"type":"response_item","payload":{{"type":"message","content":"{text}"}}}}"#)
}

struct Transcript(PathBuf);
impl Transcript {
    fn new(lines: &[String]) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "ono-launch-{}-{}.jsonl",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        fs::write(&path, lines.join("\n") + "\n").unwrap();
        Self(path)
    }
    fn conversation(&self) -> Conversation {
        Conversation {
            id: "c1".into(),
            transcript: Some(self.0.clone()),
        }
    }
}
impl Drop for Transcript {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[test]
fn an_effort_follows_the_model_on_a_start_and_a_resume() {
    let transcript = Transcript::new(&[turn("own")]);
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
                both(&Claude::default(), &conversation(), model, Some(effort)),
                [
                    format!("{flag}--effort {word} -- hi"),
                    format!("--resume c1 {flag}--effort {word} -- hi"),
                ]
            );
            assert_eq!(
                both(
                    &Codex::default(),
                    &transcript.conversation(),
                    model,
                    Some(effort)
                ),
                [
                    format!("--no-daemon {flag}{codex} -- hi"),
                    // It would forget the conversation's model.
                    format!(
                        "--no-daemon resume --model {} {codex} c1 -- hi",
                        model.unwrap_or("own")
                    ),
                ]
            );
            assert_eq!(
                both(&Agy::default(), &conversation(), model, Some(effort)),
                [
                    format!("{flag}--effort {word} --prompt-interactive hi"),
                    format!("{flag}--effort {word} --conversation c1 --prompt-interactive hi"),
                ]
            );
            assert_eq!(
                both(&Pi::default(), &conversation(), model, Some(effort)),
                [
                    format!("{flag}--thinking {word} -- hi"),
                    format!("{flag}--thinking {word} --session /t/c1.jsonl -- hi"),
                ]
            );
        }
    }
}

#[test]
fn codex_with_only_an_effort_goes_on_with_the_last_model_of_the_conversation() {
    let resume = |old: &Conversation| {
        let request = LaunchRequest {
            model: None,
            effort: Some(Effort::High),
            ..request(None)
        };
        Codex::default().resume(request, old)
    };
    let model = |lines: &[String]| match resume(&Transcript::new(lines).conversation()) {
        Ok(launch) => Some(args(&launch)[3].to_owned()),
        Err(HarnessError::UnknownModel) => None,
        Err(error) => panic!("{error}"),
    };
    let long = said(&"x".repeat(3 * 1024 * 1024));
    let cut = turn("cut")[..40].to_owned();
    for (lines, expected) in [
        (vec![turn("a"), said("hi")], Some("a")),
        (vec![turn("a"), turn("b")], Some("b")),
        // Changed after the last turn.
        (vec![turn("a"), settings("c1", "b")], Some("b")),
        (vec![settings("c1", "b"), turn("a")], Some("a")),
        // Another conversation's settings, as those of a subagent.
        (vec![turn("a"), settings("c2", "b")], Some("a")),
        // Text that looks like it is not it.
        (vec![turn("a"), said("turn_context model b")], Some("a")),
        (vec![turn("a"), long.clone()], Some("a")),
        (vec![turn("a"), cut], Some("a")),
        // The last one says nothing, so an older one could be wrong.
        (vec![turn("a"), turn("")], None),
        (
            vec![turn("a"), r#"{"type":"turn_context","payload":{}}"#.into()],
            None,
        ),
        (vec![said("hi")], None),
        (vec![], None),
    ] {
        assert_eq!(
            model(&lines).as_deref(),
            expected,
            "{:.300}",
            lines.concat()
        );
    }

    for transcript in [None, Some("/nowhere".into()), Some(std::env::temp_dir())] {
        let old = Conversation {
            id: "c1".into(),
            transcript,
        };
        assert!(matches!(resume(&old), Err(HarnessError::UnknownModel)));
        // Nothing has to be known if a model is given, or nothing is.
        for (model, effort) in [
            (Some("m"), Some(Effort::High)),
            (Some("m"), None),
            (None, None),
        ] {
            let request = LaunchRequest {
                model,
                effort,
                ..request(None)
            };
            assert!(Codex::default().resume(request, &old).is_ok());
        }
    }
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
