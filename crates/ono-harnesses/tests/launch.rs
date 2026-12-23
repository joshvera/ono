use ono_harnesses::{
    Agy, Claude, Codex, Conversation, HarnessAdapter, HarnessError, LaunchRequest, Pi,
    event::Effort,
};
use ono_rex::Launch;
use std::{
    fs,
    os::unix::fs::symlink,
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
    (config_dir, old): (&Path, &Conversation),
    model: Option<&str>,
    effort: Option<Effort>,
) -> [String; 2] {
    let request = || LaunchRequest {
        model,
        effort,
        config_dir,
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

/// The first line of every transcript.
fn about(conversation: &str) -> String {
    format!(
        r#"{{"ordinal":0,"type":"session_meta","payload":{{"id":"{conversation}","cwd":"/work"}}}}"#
    )
}

/// The transcript of `c1` in a Codex home of its own.
struct Transcript {
    home: PathBuf,
    path: PathBuf,
}
impl Transcript {
    fn of(lines: &[String]) -> Self {
        Self::new(&([&[about("c1")], lines].concat().join("\n") + "\n"))
    }
    fn new(text: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let home = std::env::temp_dir().join(format!(
            "ono-launch-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(home.join("sessions")).unwrap();
        let path = home.join("sessions/rollout-c1.jsonl");
        fs::write(&path, text).unwrap();
        Self { home, path }
    }
    fn conversation(&self) -> Conversation {
        Conversation {
            id: "c1".into(),
            transcript: Some(self.path.clone()),
        }
    }
    /// The model that `c1` goes on with if it is given only an effort.
    fn model(&self) -> Option<String> {
        model_in(&self.home, self.conversation().transcript)
    }
}
impl Drop for Transcript {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.home);
    }
}

fn model_in(home: &Path, transcript: Option<PathBuf>) -> Option<String> {
    let request = LaunchRequest {
        model: None,
        effort: Some(Effort::High),
        config_dir: home,
        ..request(None)
    };
    let old = Conversation {
        id: "c1".into(),
        transcript,
    };
    match Codex::default().resume(request, &old) {
        Ok(launch) => Some(args(&launch)[3].to_owned()),
        Err(HarnessError::UnknownModel) => None,
        Err(error) => panic!("{error}"),
    }
}

#[test]
fn an_effort_follows_the_model_on_a_start_and_a_resume() {
    let transcript = Transcript::of(&[turn("own")]);
    let elsewhere = (Path::new("/config"), &conversation());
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
                both(&Claude::default(), elsewhere, model, Some(effort)),
                [
                    format!("{flag}--effort {word} -- hi"),
                    format!("--resume c1 {flag}--effort {word} -- hi"),
                ]
            );
            assert_eq!(
                both(
                    &Codex::default(),
                    (&transcript.home, &transcript.conversation()),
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
                both(&Agy::default(), elsewhere, model, Some(effort)),
                [
                    format!("{flag}--effort {word} --prompt-interactive hi"),
                    format!("{flag}--effort {word} --conversation c1 --prompt-interactive hi"),
                ]
            );
            assert_eq!(
                both(&Pi::default(), elsewhere, model, Some(effort)),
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
    let long = said(&"x".repeat(1024 * 1024));
    for (lines, expected) in [
        (vec![turn("a"), said("hi")], Some("a")),
        (vec![turn("a"), turn("b")], Some("b")),
        (
            vec![
                turn("a"),
                r#"{"type":"turn_context","payload":{"thread_id":"c1","model":"b"}}"#.into(),
            ],
            Some("b"),
        ),
        // Changed after the last turn.
        (vec![turn("a"), settings("c1", "b")], Some("b")),
        (vec![settings("c1", "b"), turn("a")], Some("a")),
        // Another conversation's settings, as those of a subagent.
        (vec![turn("a"), settings("c2", "b")], Some("a")),
        // Text that looks like it is not it.
        (vec![turn("a"), said("turn_context model b")], Some("a")),
        // More than is read at first, also where that begins inside a line.
        (vec![turn("a"), long.clone()], Some("a")),
        (vec![turn("a"), long.clone(), said("hi")], Some("a")),
        // Damage before the last one does not matter.
        (vec![turn("a")[..40].to_owned(), turn("b")], Some("b")),
        (vec![said("hi")], None),
        (vec![], None),
    ] {
        let model = Transcript::of(&lines).model();
        assert_eq!(model.as_deref(), expected, "{:.300}", lines.concat());
    }
}

#[test]
fn a_damaged_or_strange_line_after_the_last_model_leaves_it_unknown() {
    let event = |payload: &str| format!(r#"{{"type":"event_msg","payload":{payload}}}"#);
    let context = |payload: &str| format!(r#"{{"type":"turn_context","payload":{payload}}}"#);
    let mut strange = vec![
        turn("b")[..40].to_owned(),
        String::new(),
        "null".into(),
        r#"{"payload":{"model":"b"}}"#.into(),
        r#"{"type":7,"payload":{"model":"b"}}"#.into(),
        r#"{"type":"turn_context"}"#.into(),
        r#"{"type":"event_msg"}"#.into(),
        turn(""),
        turn(" "),
        // An array is no record, though its fields could be read by their position.
        r#"["turn_context",{"model":"b"}]"#.into(),
        r#"{"type":"","payload":{"model":"b"}}"#.into(),
        r#"{"type":" ","payload":{"model":"b"}}"#.into(),
        r#"{"type":" turn_context","payload":{"model":"b"}}"#.into(),
    ];
    strange.extend(
        [
            "{}",
            "null",
            r#"["b"]"#,
            r#"{"model":null}"#,
            r#"{"model":{"name":"b"}}"#,
            // A turn of another conversation has no place here.
            r#"{"thread_id":"c2","model":"b"}"#,
            r#"{"thread_id":" ","model":"b"}"#,
            r#"{"thread_id":7,"model":"b"}"#,
        ]
        .map(context),
    );
    strange.extend(
        [
            "{}",
            r#"["thread_settings_applied","c1",{"model":"b"}]"#,
            r#"{"type":["thread_settings_applied"]}"#,
            r#"{"type":" ","thread_id":"c1","thread_settings":{"model":"b"}}"#,
            r#"{"type":"thread_settings_applied","thread_id":"","thread_settings":{"model":"b"}}"#,
            r#"{"type":"thread_settings_applied","thread_id":" ","thread_settings":{"model":"b"}}"#,
            r#"{"type":"thread_settings_applied","thread_id":"c1","thread_settings":["b"]}"#,
            // Not even another conversation's are passed over if they are damaged.
            r#"{"type":"thread_settings_applied","thread_id":"c2","thread_settings":["b"]}"#,
            r#"{"type":"thread_settings_applied","thread_id":"c2"}"#,
            r#"{"type":"thread_settings_applied"}"#,
            r#"{"type":"thread_settings_applied","thread_settings":{"model":"b"}}"#,
            r#"{"type":"thread_settings_applied","thread_id":"c1"}"#,
            r#"{"type":"thread_settings_applied","thread_id":"c1","thread_settings":"b"}"#,
            r#"{"type":"thread_settings_applied","thread_id":"c1","thread_settings":{"model":["b"]}}"#,
        ]
        .map(event),
    );
    // It is not in what is read at first.
    let long = said(&"x".repeat(1024 * 1024));
    let lines = [turn("a"), turn("b")[..40].to_owned(), long];
    assert_eq!(Transcript::of(&lines).model(), None);
    let mut taken = vec![];
    for line in strange {
        for lines in [
            vec![turn("a"), line.clone()],
            vec![turn("a"), line.clone(), said("hi")],
        ] {
            if let Some(model) = Transcript::of(&lines).model() {
                taken.push(format!("{model} despite {line}"));
            }
        }
        // The next turn settles it.
        let lines = [turn("a"), line, turn("c")];
        assert_eq!(Transcript::of(&lines).model().as_deref(), Some("c"));
    }
    assert!(taken.is_empty(), "{taken:#?}");
    // Codex ends each line. This one may have been cut off where it still parses.
    let unfinished = [about("c1"), turn("a"), turn("b")].join("\n");
    assert_eq!(Transcript::new(&unfinished).model(), None);
}

#[test]
fn a_transcript_of_another_conversation_or_home_does_not_tell_the_model() {
    let text = |first: &str| format!("{first}\n{}\n", turn("a"));
    for first in [
        about("c2"),
        // A subagent's names the one that started it as well.
        r#"{"type":"session_meta","payload":{"id":"c2","parent_thread_id":"c1"}}"#.into(),
        r#"{"type":"session_meta","payload":{}}"#.into(),
        r#"{"type":"session_meta","payload":["c1"]}"#.into(),
        r#"["session_meta",{"id":"c1"}]"#.into(),
        r#"{"type":"session_meta"}"#.into(),
        r#"{"type":"response_item","payload":{"id":"c1"}}"#.into(),
        about("c1")[..40].into(),
        turn("a"),
    ] {
        assert_eq!(Transcript::new(&text(&first)).model(), None, "{first}");
    }

    let own = Transcript::of(&[turn("a")]);
    let other = Transcript::new(&text(&about("c2")));
    let linked = own.home.join("sessions/linked.jsonl");
    symlink(&other.path, &linked).unwrap();
    assert_eq!(model_in(&own.home, Some(linked)), None);
    // The same conversation, copied into another home.
    assert_eq!(model_in(&other.home, Some(own.path.clone())), None);
    // A person can keep the sessions elsewhere.
    let home = Transcript::of(&[]);
    fs::remove_dir_all(home.home.join("sessions")).unwrap();
    symlink(own.home.join("sessions"), home.home.join("sessions")).unwrap();
    let moved = home.home.join("sessions/rollout-c1.jsonl");
    assert_eq!(model_in(&home.home, Some(moved)).as_deref(), Some("a"));

    let directory = Some(own.home.join("sessions"));
    for transcript in [None, Some("/nowhere".into()), directory] {
        assert_eq!(model_in(&own.home, transcript.clone()), None);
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
            let old = Conversation {
                id: "c1".into(),
                transcript: transcript.clone(),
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

#[test]
fn claude_unsets_config_dir_for_default_and_symlink_and_exports_for_custom() {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let root = std::env::temp_dir().join(format!(
        "ono-claude-home-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let default_dir = root.join(".claude");
    let link_dir = root.join("claude-link");
    let custom_dir = root.join("custom-claude");
    fs::create_dir_all(&default_dir).unwrap();
    fs::create_dir_all(&custom_dir).unwrap();
    symlink(&default_dir, &link_dir).unwrap();

    let adapter = Claude::default().with_home(root.clone());
    let conv = conversation();

    fn make_req(config_dir: &Path) -> LaunchRequest<'_> {
        LaunchRequest {
            config_dir,
            ..request(Some("hi"))
        }
    }

    for dir in [&default_dir, &link_dir] {
        for launch in [
            adapter.launch(make_req(dir)).unwrap(),
            adapter.resume(make_req(dir), &conv).unwrap(),
        ] {
            assert!(
                !launch
                    .env
                    .contains_key(std::ffi::OsStr::new("CLAUDE_CONFIG_DIR")),
                "should not export CLAUDE_CONFIG_DIR for {}",
                dir.display()
            );
            assert!(
                launch
                    .env_remove
                    .contains(std::ffi::OsStr::new("CLAUDE_CONFIG_DIR")),
                "should unset CLAUDE_CONFIG_DIR for {}",
                dir.display()
            );
        }
    }

    for launch in [
        adapter.launch(make_req(&custom_dir)).unwrap(),
        adapter.resume(make_req(&custom_dir), &conv).unwrap(),
    ] {
        assert_eq!(
            launch
                .env
                .get(std::ffi::OsStr::new("CLAUDE_CONFIG_DIR"))
                .map(|v| v.as_os_str()),
            Some(custom_dir.as_os_str())
        );
        assert!(
            !launch
                .env_remove
                .contains(std::ffi::OsStr::new("CLAUDE_CONFIG_DIR"))
        );
    }

    let _ = fs::remove_dir_all(&root);
}
