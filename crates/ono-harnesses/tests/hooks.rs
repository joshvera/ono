//! Payloads recorded from Claude Code 2.1.356, Codex 0.179.0, agy 1.6.2 and Pi
//! 1.10.0 with a fake model. The paths were shortened. One of agy's step counts
//! was lowered by one: the recorder ran after ono's hook in that call and had
//! counted the assignment ono had just added.
use ono_harnesses::{
    Agy, Claude, Codex, Conversation, Decision, HarnessAdapter, HarnessError, Hook, LaunchRequest,
    Moment, Pi,
    event::{Assignment, Role},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

#[derive(Deserialize)]
struct Recorded {
    case: String,
    event: String,
    /// How many steps agy's transcript had when the hook ran.
    steps: Option<usize>,
    payload: Value,
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn recorded(name: &str) -> Vec<Recorded> {
    fs::read_to_string(fixture(name))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn case(name: &str, case: &str) -> Recorded {
    recorded(name)
        .into_iter()
        .find(|recorded| recorded.case == case)
        .unwrap_or_else(|| panic!("no case {case} in {name}"))
}

fn parse<A: HarnessAdapter<Hook = Hook, Error = HarnessError>>(
    adapter: &A,
    recorded: &Recorded,
) -> Hook {
    let payload = recorded.payload.to_string();
    adapter
        .parse_hook(&recorded.event, payload.as_bytes())
        .unwrap()
}

fn assignment(instructions: &str) -> Assignment {
    Assignment {
        role: Role::Orchestrator,
        project_id: Some("p1".into()),
        project_name: Some("Ono".into()),
        instructions: instructions.into(),
        revision: 7,
    }
}

fn reply(bytes: Vec<u8>) -> Value {
    serde_json::from_slice(&bytes).unwrap()
}

/// agy reads the transcript that its payload names, as it was at that moment.
struct Transcript(PathBuf);

impl Transcript {
    fn new(text: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "ono-transcript-{}-{}.jsonl",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::write(&path, text).unwrap();
        Self(path)
    }

    fn at(conversation: &str, steps: usize) -> Self {
        let whole = fs::read_to_string(fixture(&format!("agy-{conversation}.jsonl"))).unwrap();
        let lines: Vec<_> = whole.lines().take(steps).collect();
        assert_eq!(lines.len(), steps);
        Self::new(&(lines.join("\n") + "\n"))
    }
}

impl Drop for Transcript {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn resume(adapter: &Agy, conversation: &str) {
    let request = LaunchRequest {
        cwd: Path::new("/work"),
        prompt: None,
        model: None,
        effort: None,
        conversation_id: None,
        config_dir: Path::new("/config"),
    };
    let conversation = Conversation {
        id: conversation.into(),
        transcript: None,
    };
    adapter.resume(request, &conversation).unwrap();
}

fn pre_invocation(number: u64, steps: u64, input: &str, transcript: &Path) -> Hook {
    invoke(&Agy::default(), "c", number, steps, input, transcript)
}

fn invoke(
    adapter: &Agy,
    root: &str,
    number: u64,
    steps: u64,
    input: &str,
    transcript: &Path,
) -> Hook {
    let payload = json!({
        "hookEventName": "PreInvocation",
        "conversationId": "c",
        "rootConversationId": root,
        "transcriptPath": transcript,
        "invocationNum": number,
        "initialNumSteps": steps,
        "lastUserInput": input,
    });
    adapter
        .parse_hook("PreInvocation", payload.to_string().as_bytes())
        .unwrap()
}

#[test]
fn every_recorded_payload_parses_and_names_its_conversation() {
    fn check<A: HarnessAdapter<Hook = Hook, Error = HarnessError>>(
        adapter: A,
        file: &str,
        id: &str,
        transcript: &str,
    ) {
        for recorded in recorded(file) {
            let hook = parse(&adapter, &recorded);
            assert_eq!(adapter.conversation_id(&hook), recorded.payload[id]);
            // Codex names a new subagent's own transcript there.
            let is_other = adapter.harness() == ono_harnesses::event::Harness::Codex
                && recorded.payload["agent_id"].is_string();
            let path = recorded.payload[transcript].as_str().map(Path::new);
            assert_eq!(
                adapter.transcript_path(&hook).as_deref(),
                path.filter(|_| !is_other)
            );
        }
    }
    check(
        Claude::default(),
        "hooks-claude.jsonl",
        "session_id",
        "transcript_path",
    );
    check(
        Codex::default(),
        "hooks-codex.jsonl",
        "session_id",
        "transcript_path",
    );
    check(
        Agy::default(),
        "hooks-agy.jsonl",
        "conversationId",
        "transcriptPath",
    );
    check(
        Pi::default(),
        "hooks-pi.jsonl",
        "session_id",
        "transcript_path",
    );
}

#[test]
fn claude_hooks_mean_what_they_did_when_recorded() {
    let adapter = Claude::default();
    for recorded in recorded("hooks-claude.jsonl") {
        let hook = parse(&adapter, &recorded);
        let moment = adapter.moment(&hook);
        match recorded.case.as_str() {
            "startup" | "resume" | "compact" => assert_eq!(moment, Moment::Start),
            "clear" => assert_eq!(moment, Moment::Clear),
            "prompt" => assert_eq!(moment, Moment::Prompt),
            "task_notification" => assert_eq!(moment, Moment::AgentPrompt),
            "stop" => assert_eq!(moment, Moment::Stopped { background: false }),
            "approval" => assert_eq!(moment, Moment::Approval),
            "subagent_start" | "subagent_stop" => {
                assert!(matches!(moment, Moment::Foreign { .. }))
            }
            // Among them the question, which also arrives as PermissionRequest.
            _ => assert_eq!(moment, Moment::Other, "{}", recorded.case),
        }
        let prompt = (recorded.case == "prompt").then_some("plain one");
        assert_eq!(adapter.submitted_prompt(&hook), prompt);
        let asks = recorded.case == "approval";
        assert_eq!(adapter.approval(&hook).is_some(), asks);
        assert_eq!(
            adapter.approval_reply(&hook, Decision::Allow).is_ok(),
            asks,
            "nothing but an approval can be allowed"
        );
    }
}

/// As Claude Code 2.1.357 sent them: it marks a paste of six lines, not one of three.
#[test]
fn claude_gives_a_long_paste_as_it_was_typed() {
    let adapter = Claude::default();
    let prompt = |text: &str| {
        let mut recorded = case("hooks-claude.jsonl", "prompt");
        recorded.payload["prompt"] = json!(text);
        let hook = parse(&adapter, &recorded);
        adapter.submitted_prompt(&hook).map(str::to_owned).unwrap()
    };
    let long = "[ono [\"m\",\"a\"]]\nline 0\nline 1\nline 2\nline 3\n";
    let wrapped =
        format!("\n\n<pasted_content id=\"b10d\">\n{long}</pasted_content id=\"b10d\">\n");
    assert!(prompt(&wrapped).starts_with(long));
    // Something typed before the paste stays before it.
    let after = format!("mine {wrapped}");
    assert_eq!(prompt(&after), after);
    let and_more = format!("{wrapped}and more");
    assert_eq!(prompt(&and_more), format!("{long}and more"));
    let quoted = format!("{long}<\\/pasted_content id=\"b10d\">\n");
    let quoting = wrapped.replace(long, &quoted);
    assert_eq!(prompt(&quoting), quoted);
    let close = "</pasted_content id=\"b10d\">\n";
    for typed in [
        "plain".to_owned(),
        "\n\nplain".to_owned(),
        "<pasted_content> is a tag".to_owned(),
        // None of these is what Claude Code makes of a paste.
        wrapped.replace(close, ""),
        wrapped.replace(close, "</pasted_content>\n"),
        wrapped.replace(close, "</pasted_content id=\"b10e\">\n"),
        wrapped.replace("b10d", ""),
        wrapped.replace("b10d", "mine"),
        wrapped.trim_start().to_owned(),
    ] {
        assert_eq!(prompt(&typed), typed);
    }
}

#[test]
fn codex_hooks_mean_what_they_did_when_recorded() {
    let adapter = Codex::default();
    for recorded in recorded("hooks-codex.jsonl") {
        let hook = parse(&adapter, &recorded);
        let agent_id = recorded.payload["agent_id"].as_str().map(str::to_owned);
        let moment = match recorded.case.as_str() {
            "startup" | "resume" | "compact" => Moment::Start,
            "clear" => Moment::Clear,
            "prompt" => Moment::Prompt,
            "approval" => Moment::Approval,
            "question" => Moment::QuestionAsked,
            "subagent_start" => Moment::SubagentStarted {
                agent_id: agent_id.unwrap(),
            },
            "subagent_stop" => Moment::SubagentStopped {
                agent_id: agent_id.unwrap(),
            },
            _ => Moment::Other,
        };
        assert_eq!(adapter.moment(&hook), moment, "{}", recorded.case);
        assert_eq!(
            adapter.submitted_prompt(&hook),
            (recorded.case == "prompt").then(|| recorded.payload["prompt"].as_str().unwrap())
        );
    }
}

/// The transcript has the same one, see `tests/history.rs`.
#[test]
fn a_prompt_hook_gives_the_harnesss_own_id_where_there_is_one() {
    let natives = |adapter: &dyn Fn(&Recorded) -> Hook, name| {
        let mut prompts = 0;
        for recorded in recorded(name) {
            let hook = adapter(&recorded);
            let expected = match recorded.event.as_str() {
                "UserPromptSubmit" => {
                    // Also what a job gives the agent. A prompt that is queued behind it
                    // has the same one.
                    prompts += u32::from(hook_has_prompt(&recorded));
                    let id = recorded.payload.get("prompt_id");
                    id.or(recorded.payload.get("turn_id")).cloned()
                }
                _ => None,
            };
            assert_eq!(
                hook.native().map(Value::from),
                expected,
                "{}",
                recorded.case
            );
        }
        prompts
    };
    assert!(natives(&|r| parse(&Claude::default(), r), "hooks-claude.jsonl") > 0);
    assert!(natives(&|r| parse(&Codex::default(), r), "hooks-codex.jsonl") > 0);
    assert_eq!(
        natives(&|r| parse(&Agy::default(), r), "hooks-agy.jsonl"),
        0
    );
    assert_eq!(natives(&|r| parse(&Pi::default(), r), "hooks-pi.jsonl"), 0);
}
/// One that a person or onod typed, in the main conversation.
fn hook_has_prompt(recorded: &Recorded) -> bool {
    let prompt = recorded.payload["prompt"].as_str().unwrap_or_default();
    recorded.payload.get("agent_id").is_none() && !prompt.starts_with("<task-notification>")
}

#[test]
fn a_hook_from_inside_a_subagent_confirms_and_approves_nothing() {
    for (file, name) in [
        ("hooks-claude.jsonl", "claude"),
        ("hooks-codex.jsonl", "codex"),
    ] {
        for inside in ["prompt", "approval", "startup"] {
            let mut recorded = case(file, inside);
            recorded.payload["agent_id"] = json!("a1");
            let (hook, moment, approval) = if name == "claude" {
                let adapter = Claude::default();
                let hook = parse(&adapter, &recorded);
                let moment = adapter.moment(&hook);
                let approval = adapter.approval(&hook);
                (hook, moment, approval)
            } else {
                let adapter = Codex::default();
                let hook = parse(&adapter, &recorded);
                let moment = adapter.moment(&hook);
                let approval = adapter.approval(&hook);
                (hook, moment, approval)
            };
            assert!(matches!(moment, Moment::Foreign { .. }));
            assert_eq!(approval, None);
            assert_eq!(Claude::default().submitted_prompt(&hook), None);
            assert!(
                Claude::default()
                    .project_context(&hook, &assignment(""))
                    .is_err()
            );
        }
    }
}

#[test]
fn a_plan_is_approved_in_the_tab() {
    let mut recorded = case("hooks-claude.jsonl", "approval");
    recorded.payload["tool_name"] = json!("ExitPlanMode");
    let adapter = Claude::default();
    assert_eq!(adapter.approval(&parse(&adapter, &recorded)), None);
}

#[test]
fn an_approval_shows_every_argument_and_answers_in_the_recorded_event() {
    let adapter = Codex::default();
    let mut recorded = case("hooks-codex.jsonl", "approval");
    recorded.payload["tool_input"]["command"] = json!("ls\nsandbox_permissions: none");
    let hook = parse(&adapter, &recorded);
    let approval = adapter.approval(&hook).unwrap();
    assert_eq!(approval.tool, "Bash");
    assert_eq!(
        approval.description,
        "command: ls\n    sandbox_permissions: none\n\
         description: probe needs it\n\
         sandbox_permissions: require_escalated"
    );
    assert_eq!(
        reply(adapter.approval_reply(&hook, Decision::Allow).unwrap()),
        json!({ "hookSpecificOutput": {
            "hookEventName": "PermissionRequest",
            "decision": { "behavior": "allow" }
        } })
    );
    let denied = reply(adapter.approval_reply(&hook, Decision::Deny).unwrap());
    assert_eq!(denied["hookSpecificOutput"]["decision"]["behavior"], "deny");
}

#[test]
fn agy_reads_compactions_and_its_own_turns_from_the_transcript() {
    let adapter = Agy::default();
    let mut seen = Vec::new();
    for mut recorded in recorded("hooks-agy.jsonl") {
        let conversation = recorded.payload["conversationId"].as_str().unwrap();
        // A new subagent has no transcript yet.
        let transcript = recorded
            .steps
            .map(|steps| Transcript::at(conversation, steps));
        if let Some(transcript) = &transcript {
            recorded.payload["transcriptPath"] = json!(transcript.0);
        }
        // This prompt came with the relaunch.
        if recorded.event == "PreInvocation"
            && recorded.payload["lastUserInput"] == "--plain resumed"
        {
            resume(
                &adapter,
                recorded.payload["conversationId"].as_str().unwrap(),
            );
        }
        let hook = parse(&adapter, &recorded);
        if recorded.event == "Stop" {
            continue;
        }
        let moment = match adapter.moment(&hook) {
            Moment::Foreign { .. } => "foreign".to_owned(),
            moment => format!("{moment:?}"),
        };
        seen.push((
            recorded.case,
            moment,
            adapter.submitted_prompt(&hook).unwrap_or("").to_owned(),
        ));
    }
    let expected = [
        ("live", "Start", ""),
        ("live", "Prompt", "--dash plain launch"),
        ("live", "Prompt", "T_HANG now"),
        ("live", "Prompt", "T_ERR now"),
        ("live", "Prompt", "T_TOOL now"),
        ("live", "Prompt", "T_SUB now"),
        ("live", "foreign", ""),
        ("live", "foreign", ""),
        // The model's second call, after the tool.
        ("live", "Other", ""),
        // The subagent is done. `lastUserInput` is still "T_SUB now".
        ("live", "AgentPrompt", ""),
        ("live", "Prompt", "plain again"),
        ("live2", "Start", ""),
        ("live2", "Prompt", "plain first"),
        ("live2", "Other", "/compact"),
        // The first call after the checkpoint.
        ("live2", "Start", "plain second"),
        ("live2", "Start", ""),
        ("live2", "Prompt", "plain third"),
        // Resumed. ono's text is still there, but a resume always counts as a start.
        ("live2", "Start", "--plain resumed"),
    ];
    let seen: Vec<_> = seen
        .iter()
        .map(|(case, moment, prompt)| (case.as_str(), moment.as_str(), prompt.as_str()))
        .collect();
    assert_eq!(seen, expected);
}

const USER: &str = r#"{"step_index":0,"type":"USER_INPUT","content":"hi"}"#;
const ASSIGNED: &str =
    r#"{"step_index":1,"type":"SYSTEM_MESSAGE","content":"<ono-assignment revision=\"1\">"}"#;
const CHECKPOINT: &str =
    r#"{"step_index":2,"type":"CHECKPOINT","content":"it had <ono-assignment"}"#;
const RESULT: &str = r#"{"step_index":3,"type":"GENERIC","content":"ok"}"#;

#[test]
fn agy_gets_its_assignment_back_after_a_compaction_inside_a_turn() {
    let compacted = Transcript::new(&[USER, ASSIGNED, CHECKPOINT, RESULT, ""].join("\n"));
    let hook = pre_invocation(3, 4, "hi", &compacted.0);
    let adapter = Agy::default();
    assert_eq!(adapter.moment(&hook), Moment::Start);
    assert_eq!(adapter.submitted_prompt(&hook), None);
    assert!(adapter.project_context(&hook, &assignment("")).is_ok());

    // Once it is back, the next call adds nothing.
    let again = ASSIGNED.replace("\"step_index\":1", "\"step_index\":4");
    let back = Transcript::new(&[USER, ASSIGNED, CHECKPOINT, RESULT, &again, ""].join("\n"));
    let hook = pre_invocation(4, 5, "hi", &back.0);
    assert_eq!(adapter.moment(&hook), Moment::Other);
}

#[test]
fn agy_resuming_a_conversation_that_never_had_an_assignment_starts() {
    let transcript = Transcript::new(&format!("{USER}\n"));
    let hook = pre_invocation(0, 1, "hi", &transcript.0);
    assert_eq!(Agy::default().moment(&hook), Moment::Start);
    assert_eq!(Agy::default().submitted_prompt(&hook), Some("hi"));
}

#[test]
fn agys_first_prompt_after_a_resume_is_a_start_and_the_next_is_not() {
    let adapter = Agy::default();
    let mut recorded = recorded("hooks-agy.jsonl")
        .into_iter()
        .find(|recorded| {
            recorded.event == "PreInvocation"
                && recorded.payload["lastUserInput"] == "--plain resumed"
        })
        .unwrap();
    let conversation = recorded.payload["conversationId"].as_str().unwrap();
    let transcript = Transcript::at(conversation, recorded.steps.unwrap());
    resume(&adapter, conversation);
    recorded.payload["transcriptPath"] = json!(transcript.0);

    let hook = parse(&adapter, &recorded);
    assert_eq!(adapter.moment(&hook), Moment::Start);
    assert_eq!(adapter.submitted_prompt(&hook), Some("--plain resumed"));
    assert!(adapter.project_context(&hook, &assignment("")).is_ok());

    let hook = parse(&adapter, &recorded);
    assert_eq!(adapter.moment(&hook), Moment::Prompt);
    assert_eq!(adapter.submitted_prompt(&hook), Some("--plain resumed"));
}

#[test]
fn an_agy_resume_waits_for_a_call_that_can_take_the_assignment() {
    let assigned = Transcript::new(&[ASSIGNED, &USER.replace(":0,", ":2,"), ""].join("\n"));
    let adapter = Agy::default();
    resume(&adapter, "other");
    resume(&adapter, "c");
    let call = |root, input| invoke(&adapter, root, 0, 3, input, &assigned.0);

    let subagent = call("parent", "hi");
    assert!(matches!(adapter.moment(&subagent), Moment::Foreign { .. }));
    assert_eq!(adapter.moment(&call("c", "/compact")), Moment::Other);
    assert_eq!(adapter.moment(&call("c", "hi")), Moment::Start);
    // The other conversation's resume says nothing about this one.
    assert_eq!(adapter.moment(&call("c", "hi")), Moment::Prompt);
}

#[test]
fn agy_confirms_a_prompt_even_without_a_readable_transcript() {
    let adapter = Agy::default();
    let broken = Transcript::new("not json\n{\"step_index\":");
    for path in [
        Path::new("/nonexistent/transcript"),
        Path::new("/dev/null"),
        &broken.0,
    ] {
        let hook = pre_invocation(0, 9, "hi", path);
        assert_eq!(adapter.moment(&hook), Moment::Start);
        assert_eq!(adapter.submitted_prompt(&hook), Some("hi"));
        // In the middle of a turn it would add the text at every call.
        let hook = pre_invocation(1, 9, "hi", path);
        assert_eq!(adapter.moment(&hook), Moment::Other);
    }
}

#[test]
fn agy_adds_nothing_to_a_compact_command() {
    let transcript = Transcript::new(&[USER, ASSIGNED, CHECKPOINT, ""].join("\n"));
    let hook = pre_invocation(0, 1, "/compact", &transcript.0);
    let adapter = Agy::default();
    assert_eq!(adapter.moment(&hook), Moment::Other);
    // A person typed it, which an attempt in progress has to know.
    assert_eq!(adapter.submitted_prompt(&hook), Some("/compact"));
    assert!(matches!(
        adapter.project_context(&hook, &assignment("")),
        Err(HarnessError::NoContext { .. })
    ));
}

#[test]
fn pi_says_in_its_own_payload_whether_it_is_a_start() {
    let adapter = Pi::default();
    let seen: Vec<_> = recorded("hooks-pi.jsonl")
        .iter()
        .map(|recorded| {
            let hook = parse(&adapter, recorded);
            let prompt = adapter.submitted_prompt(&hook).unwrap().to_owned();
            (adapter.moment(&hook), prompt)
        })
        .collect();
    let expected = [
        (Moment::Start, "plain first"),
        (Moment::Prompt, "plain second"),
        // After /new, then after a resume.
        (Moment::Start, "plain third"),
        (Moment::Start, "--plain resumed"),
        (Moment::Start, "plain first"),
        (Moment::Prompt, "plain more"),
        // After /compact.
        (Moment::Start, "plain second"),
    ]
    .map(|(moment, prompt)| (moment, prompt.to_owned()));
    assert_eq!(seen, expected);

    let mut custom = case("hooks-pi.jsonl", "live2");
    custom.payload["prompt"] = Value::Null;
    custom.payload["start"] = json!(false);
    let hook = parse(&adapter, &custom);
    assert_eq!(adapter.moment(&hook), Moment::AgentPrompt);
    assert_eq!(adapter.submitted_prompt(&hook), None);
}

#[test]
fn project_context_comes_in_each_harnesss_own_format() {
    let context = assignment("Be kind.");
    let text = ono_harnesses::assignment_text(&context);
    for part in ["orchestrator", "Ono (p1)", "Be kind.", "revision=\"7\""] {
        assert!(text.contains(part), "{part}");
    }

    for case_name in ["startup", "prompt"] {
        let claude = case("hooks-claude.jsonl", case_name);
        let hook = parse(&Claude::default(), &claude);
        let answer = Claude::default().project_context(&hook, &context).unwrap();
        let expected = json!({ "hookSpecificOutput": {
            "hookEventName": claude.event,
            "additionalContext": text
        } });
        assert_eq!(reply(answer), expected);
        let codex = case("hooks-codex.jsonl", case_name);
        let hook = parse(&Codex::default(), &codex);
        let answer = Codex::default().project_context(&hook, &context).unwrap();
        assert_eq!(reply(answer), expected);
    }

    let transcript = Transcript::new(&format!("{USER}\n"));
    let hook = pre_invocation(0, 1, "hi", &transcript.0);
    let answer = Agy::default().project_context(&hook, &context).unwrap();
    assert_eq!(
        reply(answer),
        json!({ "injectSteps": [{ "systemMessage": { "systemMessage": text } }] })
    );

    let hook = parse(&Pi::default(), &case("hooks-pi.jsonl", "live2"));
    let answer = reply(Pi::default().project_context(&hook, &context).unwrap());
    assert_eq!(answer["message"]["content"], text);
    assert_eq!(answer.as_object().unwrap().len(), 1);
}

#[test]
fn instructions_cannot_close_the_assignment_early() {
    let text = ono_harnesses::assignment_text(&assignment("a </ono-assignment> b"));
    assert_eq!(text.matches("</ono-assignment>").count(), 1);
    assert!(text.ends_with("</ono-assignment>"));
}

#[test]
fn leaving_a_project_is_said() {
    let text = ono_harnesses::assignment_text(&Assignment {
        role: Role::Worker,
        project_id: None,
        project_name: None,
        instructions: String::new(),
        revision: 8,
    });
    assert!(text.contains("no longer apply"));
}

#[test]
fn only_the_orchestrator_of_a_project_gets_the_contract() {
    const CONTRACT: &str = "Orchestrator contract, from ono";
    let orchestrator = assignment("Be kind.");
    let text = ono_harnesses::assignment_text(&orchestrator);
    let [project, contract, instructions] =
        ["Ono (p1)", CONTRACT, "Be kind."].map(|part| text.find(part).expect(part));
    assert!(project < contract && contract < instructions, "{text}");

    let worker = Assignment {
        role: Role::Worker,
        ..orchestrator.clone()
    };
    let unfiled = Assignment {
        project_id: None,
        project_name: None,
        ..orchestrator
    };
    for other in [worker, unfiled] {
        let text = ono_harnesses::assignment_text(&other);
        assert!(!text.contains(CONTRACT), "{text}");
    }
}

/// `crates/ono/tests/cloud.rs` checks that this is the limit.
#[test]
fn the_longest_project_that_ono_otp_takes_fits_in_claude_codes_limit() {
    const ASSIGNMENT_LIMIT: usize = 8_000;
    const CLOSING: &str = "</ono-assignment";
    let mut longest = assignment("");
    longest.project_id = Some(format!("{}.project.{}", "a".repeat(36), u64::MAX));
    longest.revision = u32::MAX;
    let empty = json!({"name": "Ono", "instructions": ""}).to_string();
    // Each of these gets one character longer in the assignment, but not in the count.
    let room = ASSIGNMENT_LIMIT - empty.len();
    longest.instructions = CLOSING.repeat(room / CLOSING.len());
    longest.instructions += &"x".repeat(room % CLOSING.len());

    let hook = parse(&Claude::default(), &case("hooks-claude.jsonl", "startup"));
    let answer = Claude::default().project_context(&hook, &longest).unwrap();
    let context = reply(answer)["hookSpecificOutput"]["additionalContext"].to_string();
    assert!(context.contains("Orchestrator contract"));
}

#[test]
fn claude_refuses_context_it_would_cut_off() {
    let hook = parse(&Claude::default(), &case("hooks-claude.jsonl", "startup"));
    let long = assignment(&"x".repeat(10_000));
    assert!(matches!(
        Claude::default().project_context(&hook, &long),
        Err(HarnessError::ContextTooLong { limit: 10_000, .. })
    ));
}

#[test]
fn a_malformed_payload_is_an_error_and_never_a_guess() {
    let claude = Claude::default();
    let start = case("hooks-claude.jsonl", "startup").payload.to_string();
    assert!(matches!(
        claude.parse_hook("UserPromptSubmit", start.as_bytes()),
        Err(HarnessError::WrongEvent { .. } | HarnessError::Payload { .. })
    ));
    assert!(matches!(
        claude.parse_hook("Stop", start.as_bytes()),
        Err(HarnessError::WrongEvent { .. })
    ));
    for payload in ["", "[]", r#"{"hook_event_name":"SessionStart"}"#] {
        assert!(matches!(
            claude.parse_hook("SessionStart", payload.as_bytes()),
            Err(HarnessError::Payload { .. })
        ));
    }
    let nobody = r#"{"hook_event_name":"Stop","session_id":" "}"#;
    assert!(matches!(
        claude.parse_hook("Stop", nobody.as_bytes()),
        Err(HarnessError::MissingConversation { .. })
    ));
    // Without this field a subagent could pass as the main conversation.
    let rootless = r#"{"hookEventName":"Stop","conversationId":"c"}"#;
    assert!(matches!(
        Agy::default().parse_hook("Stop", rootless.as_bytes()),
        Err(HarnessError::Payload { .. })
    ));
}

#[test]
fn only_main_stops_with_background_work_arm_a_rest() {
    let claude = Claude::default();
    let agy = Agy::default();
    for background in [true, false] {
        let jobs = if background {
            vec![json!({"id":"job"})]
        } else {
            vec![]
        };
        let mut payload =
            json!({"hook_event_name":"Stop","session_id":"s","background_tasks":jobs});
        let hook = claude
            .parse_hook("Stop", &serde_json::to_vec(&payload).unwrap())
            .unwrap();
        assert_eq!(claude.moment(&hook), Moment::Stopped { background });
        payload["agent_id"] = json!("child");
        let child = claude
            .parse_hook("Stop", &serde_json::to_vec(&payload).unwrap())
            .unwrap();
        assert!(matches!(claude.moment(&child), Moment::Foreign { .. }));
        let mut payload = json!({"hookEventName":"Stop","conversationId":"s","rootConversationId":"s","fullyIdle":!background});
        let hook = agy
            .parse_hook("Stop", &serde_json::to_vec(&payload).unwrap())
            .unwrap();
        assert_eq!(agy.moment(&hook), Moment::Stopped { background });
        payload["conversationId"] = json!("child");
        let child = agy
            .parse_hook("Stop", &serde_json::to_vec(&payload).unwrap())
            .unwrap();
        assert!(matches!(agy.moment(&child), Moment::Foreign { .. }));
    }
}
