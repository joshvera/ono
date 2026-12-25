//! onod, `ono`, the installed hooks and Rex together, around a scripted agent.
//! `first_idle.rs` has the real ones.
#![cfg(unix)]
mod support;

use ono_harnesses::event::{
    Assignment, BusyState, Delivery, DeliveryResult, Event, Harness, HostReport, HostResult,
    Lifecycle, Outcome, Role, Stop, StopResult,
};
use onod::{
    delivery::Slot,
    engine::{Action, Engine, HostCommand, Next},
    ipc::{OpenTab, Placement, SessionView},
    log::Log,
    requests::{Plan, Requests},
};
use serde::Deserialize;
use std::{
    cell::Cell,
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    process::Stdio,
    time::Duration,
};
use support::Rig;

/// onod means to answer within a second. The rest is for the disk, which other
/// tests keep busy. A hook that waited for Rex would take three seconds or more.
const HOOK_LIMIT_MS: u32 = 2000;

#[derive(Debug, Deserialize)]
struct Seen {
    prompt: String,
    /// What the hook gave the agent to add.
    context: String,
}

fn seen(rig: &Rig) -> Vec<Seen> {
    fs::read_to_string(rig.file("agent.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn mail(session: &str, attempt: &str, text: &str) -> Delivery {
    Delivery {
        message: format!("message of {attempt}"),
        session: session.into(),
        attempt: attempt.into(),
        text: text.into(),
        seen: None,
    }
}

/// Repeats the delivery, as the worker does, until it is taken.
fn deliver(rig: &Rig, delivery: &Delivery) {
    rig.wait(&delivery.session, "Delivered", || {
        match rig.with(|e| e.deliver(delivery)) {
            DeliveryResult::Delivered => Some(()),
            DeliveryResult::Busy {
                state: BusyState::Unconfirmed | BusyState::Dirty,
            }
            | DeliveryResult::SessionEnded => panic!("{}", rig.explain(&delivery.session)),
            DeliveryResult::Busy { .. } => None,
        }
    });
}

fn outcomes(rig: &Rig, id: &str) -> Vec<Outcome> {
    rig.events(id)
        .iter()
        .filter_map(|e| match e.event {
            Lifecycle::TurnEnded { outcome, .. } => Some(outcome),
            _ => None,
        })
        .collect()
}

fn turns(rig: &Rig, id: &str, count: usize) {
    rig.wait(id, "the turn to end", || {
        (outcomes(rig, id).len() == count && rig.session(id, |s| s.gate_open())).then_some(())
    });
    assert_eq!(outcomes(rig, id), vec![Outcome::Completed; count]);
}

fn assignment(revision: u32, instructions: &str) -> Assignment {
    Assignment {
        role: Role::Worker,
        project_id: None,
        project_name: None,
        instructions: instructions.into(),
        revision,
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn the_assignment_is_added_once_per_revision_and_only_by_the_tabs_own_agent() {
    let rig = Rig::scripted();
    let id = rig.open();
    // Its start hook is over, so only a prompt can bring the assignment.
    rig.until_ready(&id);
    rig.with(|e| e.assign(&id, assignment(1, "first instructions")));
    deliver(&rig, &mail(&id, "a", "delivered prompt"));
    turns(&rig, &id, 1);
    rig.say(&id, "typed prompt");
    turns(&rig, &id, 2);
    rig.with(|e| e.assign(&id, assignment(2, "second instructions")));
    rig.say(&id, "NESTED prompt");
    turns(&rig, &id, 3);
    rig.say(&id, "last prompt");
    turns(&rig, &id, 4);

    let seen = seen(&rig);
    let [delivered, typed, revised, nested, last] = &seen[..] else {
        panic!("{seen:#?}");
    };
    // The conversation lacks it, so the delivered text has it, and its hook adds nothing.
    assert!(delivered.prompt.contains("first instructions"));
    assert!(delivered.prompt.contains("\ndelivered prompt\n"));
    assert_eq!(delivered.context, "");
    assert_eq!(
        (typed.prompt.as_str(), typed.context.as_str()),
        ("typed prompt", "")
    );
    assert!(
        revised.context.contains("second instructions"),
        "{revised:?}"
    );
    assert_eq!(nested.prompt, "a prompt of the nested agent");
    assert_eq!(nested.context, "");
    assert_eq!(last.context, "");
    let journal = rig.journal();
    assert!(
        journal.contains("another agent in the tab sent it"),
        "{journal}"
    );
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_delivery_has_the_assignment_only_if_the_conversation_may_lack_it() {
    let rig = Rig::scripted();
    let id = rig.open();
    rig.until_ready(&id);
    rig.with(|e| e.assign(&id, assignment(1, "the instructions")));
    let count = Cell::new(0);
    // Whether the text of a delivery has it, and whether its hook adds it.
    let delivered = || {
        count.set(count.get() + 1);
        let n = count.get();
        deliver(&rig, &mail(&id, &format!("a{n}"), &format!("prompt {n}")));
        turns(&rig, &id, n);
        let last = seen(&rig).pop().unwrap();
        assert!(last.prompt.contains(&format!("\nprompt {n}\n")), "{last:?}");
        assert_eq!(
            last.prompt.contains("ono-assignment"),
            last.prompt.contains("the instructions")
        );
        (
            last.prompt.contains("the instructions"),
            last.context.contains("the instructions"),
        )
    };
    // What the start hook adds.
    let says = |command: &str| {
        let before = seen(&rig).len();
        rig.say(&id, command);
        rig.wait(&id, command, || (seen(&rig).len() > before).then_some(()));
        let last = seen(&rig).pop().unwrap();
        assert_eq!(last.prompt, command);
        last.context.contains("the instructions")
    };
    let (full, bare, added) = ((true, false), (false, false), (false, true));

    assert_eq!(delivered(), full);
    assert_eq!(delivered(), bare);
    for command in ["/compact", "/clear"] {
        assert!(says(command));
        rig.until_told(&id);
        assert_eq!(delivered(), bare, "after {command}");
    }
    // The next hook shows another conversation, but not that this one was compacted.
    assert!(!rig.out_of_reach(|| says("/clear")));
    assert_eq!(delivered(), added);
    assert!(!rig.out_of_reach(|| says("/compact")));
    for _ in count.get()..51 {
        assert_eq!(delivered(), bare);
    }
    assert_eq!(delivered(), full, "after fifty without it");
    assert_eq!(delivered(), bare);
}

/// Pi tells of a compaction until a hook succeeds.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_hook_of_pi_fails_as_long_as_onod_may_not_know_its_tab_yet() {
    let mut rig = Rig::scripted();
    let id = rig.open();
    rig.until_ready(&id);
    let succeeds = |rig: &Rig, harness: &str| {
        let mut hook = rig.command(&["hook", "--harness", harness, "--event", "a_hook"]);
        let output = hook.stdin(Stdio::null()).output().unwrap();
        assert_eq!(output.stdout, b"");
        output.status.success()
    };
    assert!(succeeds(&rig, "pi"), "it is in no tab of a session");

    rig.stop_daemon();
    rig.signal_rex("STOP");
    rig.launch_daemon();
    let results = ["pi", "claude"].map(|harness| succeeds(&rig, harness));
    rig.signal_rex("CONT");
    assert_eq!(results, [false, true]);
    rig.wait(&id, "the tab to be known", || {
        succeeds(&rig, "pi").then_some(())
    });
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_hook_from_outside_every_tab_changes_nothing_and_is_logged() {
    let rig = Rig::scripted();
    let id = rig.open();
    rig.with(|e| e.assign(&id, assignment(1, "secret instructions")));
    let mut hook = rig
        .command(&["hook", "--harness", "claude", "--event", "UserPromptSubmit"])
        // What a tool of the agent inherits proves nothing.
        .env(
            "REX_BLOCK",
            rig.session(&id, |s| s.place().unwrap().tab.clone()),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let payload =
        format!(r#"{{"hook_event_name":"UserPromptSubmit","session_id":"{id}","prompt":"hello"}}"#);
    let mut stdin = hook.stdin.take().unwrap();
    stdin.write_all(payload.as_bytes()).unwrap();
    drop(stdin);
    let output = hook.wait_with_output().unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"");
    let journal = rig.journal();
    assert!(
        journal.contains("refused a UserPromptSubmit hook of Claude: it runs in no tab"),
        "{journal}"
    );
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI and login")]
fn hooks_are_accepted_under_a_root_process_of_another_user() {
    let rig = Rig::scripted();
    let agent = rig.agent();
    let program = rig.file("in-login");
    // `login` runs as root, as it does in a tab with the person's own shell.
    let script = format!(
        "#!/bin/sh\nexec /usr/bin/login -flpq \"$(id -un)\" \"{}\" \"$@\"\n",
        agent.display()
    );
    fs::write(&program, script).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let open = OpenTab {
        program: Some(program),
        ..tab(&rig)
    };
    assert_eq!(
        command(&rig, "r", "s", Action::Open(Box::new(open))).1,
        HostResult::Ok
    );
    deliver(&rig, &mail("s", "a", "under login"));
    turns(&rig, "s", 1);
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_turn_that_ends_while_onod_is_down_is_reported_after_the_restart() {
    let mut rig = Rig::scripted();
    let id = rig.open();
    let mut watch = rig
        .command(&["watch", &id, "--all", "--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut watched = BufReader::new(watch.stdout.take().unwrap())
        .lines()
        .map(|line| serde_json::from_str::<Event>(&line.unwrap()).unwrap());
    let long = mail(&id, "a", "HOLD on");
    deliver(&rig, &long);
    let turn = watched
        .find(|e| e.event == Lifecycle::Working)
        .expect("the turn in ono watch")
        .id;
    // If onod stopped before it knew that this is our turn, a person would have
    // to clear the tab.
    rig.wait(&id, "the turn to be seen", || {
        rig.session(&id, |s| matches!(s.slot(), Slot::Free))
            .then_some(())
    });
    rig.stop_daemon();
    let status = watch.wait().unwrap();
    assert!(!status.success(), "watch says that onod has stopped");

    fs::write(rig.file("finish"), "").unwrap();
    rig.start_daemon();
    turns(&rig, &id, 1);
    let ended = rig.events(&id).into_iter().find_map(|e| match e.event {
        Lifecycle::TurnEnded { turn, .. } => Some(turn),
        _ => None,
    });
    assert_eq!(ended, Some(turn), "{}", rig.explain(&id));
    // A retry of the old delivery is answered, and the next one is typed.
    assert_eq!(rig.with(|e| e.deliver(&long)), DeliveryResult::Delivered);
    deliver(&rig, &mail(&id, "b", "after the restart"));
    turns(&rig, &id, 2);
    assert_eq!(seen(&rig).len(), 2);
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn hooks_are_answered_within_a_second_while_rex_hangs() {
    let rig = Rig::scripted();
    let id = rig.open();
    deliver(&rig, &mail(&id, "a", "ASK on"));
    let took = || -> Vec<u32> {
        fs::read_to_string(rig.file("hooks.txt"))
            .unwrap_or_default()
            .lines()
            .map(|line| line.parse().unwrap())
            .collect()
    };
    rig.wait(&id, "hooks", || (!took().is_empty()).then_some(()));
    rig.signal_rex("STOP");
    let before = took().len();
    let stop = Stop {
        session: id.clone(),
        turn: rig.session(&id, |s| s.turn().unwrap().to_owned()),
    };
    assert_eq!(rig.with(|e| e.stop(&stop)), StopResult::Unavailable);
    // Rex's driver gives up on that read after five seconds. Then onod has to
    // connect again.
    std::thread::sleep(Duration::from_secs(9));
    let during = took().split_off(before);
    rig.signal_rex("CONT");
    fs::write(rig.file("finish"), "").unwrap();
    assert!(!during.is_empty(), "no hook came back");
    assert!(during.iter().all(|ms| *ms < HOOK_LIMIT_MS), "{during:?}");
    turns(&rig, &id, 1);
    deliver(&rig, &mail(&id, "b", "after the hang"));
}

/// Runs `ono` against a hung Rex, and has the hook of a delivered prompt arrive
/// while that waits. The hook itself needs Rex too, to see the turn.
fn a_hook_confirms_during(command: impl Fn(&str) -> Vec<String>) {
    let rig = Rig::scripted();
    let id = rig.open();
    let delivery = mail(&id, "a", "LATE prompt");
    rig.wait(&id, "the prompt to reach the agent", || {
        rig.with(|e| e.deliver(&delivery));
        rig.file("got").exists().then_some(())
    });
    rig.signal_rex("STOP");
    let args = command(&id);
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let mut waiting = rig
        .command(&args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // Long enough for onod to have asked Rex, far less than it waits for an answer.
    std::thread::sleep(Duration::from_millis(700));
    assert!(
        waiting.try_wait().unwrap().is_none(),
        "{args:?} did not wait"
    );
    fs::write(rig.file("go"), "").unwrap();
    let took: u32 = rig.wait(&id, "the hook to return", || {
        fs::read_to_string(rig.file("took")).ok()?.parse().ok()
    });
    let result = rig.with(|e| e.deliver(&delivery));
    rig.signal_rex("CONT");
    waiting.wait().unwrap();
    assert!(
        took < HOOK_LIMIT_MS,
        "{args:?} held up a hook for {took} ms"
    );
    assert_eq!(result, DeliveryResult::Delivered, "{args:?}");
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_hook_confirms_its_prompt_while_a_focus_waits_for_rex() {
    a_hook_confirms_during(|id| vec!["open".into(), id.into()]);
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_hook_confirms_its_prompt_while_an_open_waits_for_rex() {
    a_hook_confirms_during(|_| vec!["open".into(), "--harness".into(), "claude".into()]);
}

fn tab(rig: &Rig) -> OpenTab {
    OpenTab {
        harness: Harness::Claude,
        cwd: rig.file(""),
        config_dir: rig.config(),
        placement: Placement::Group("tests".into()),
        prompt: None,
        model: None,
        effort: None,
        resumed_from: None,
        label: None,
        program: Some(rig.agent()),
        env: Default::default(),
    }
}

fn command(rig: &Rig, request: &str, session: &str, action: Action) -> (String, HostResult) {
    let command = HostCommand {
        request: request.into(),
        session: session.into(),
        action,
    };
    match rig.command_from_worker(&command) {
        HostReport::HostResult {
            session, result, ..
        } => (session, result),
        other => panic!("{other:?}"),
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_command_that_failed_without_rex_can_be_repeated() {
    let mut rig = Rig::scripted();
    let open = HostCommand {
        request: "open".into(),
        session: "s".into(),
        action: Action::Open(Box::new(tab(&rig))),
    };
    let delete = HostCommand {
        request: "delete".into(),
        session: "s".into(),
        action: Action::Delete { erase: false },
    };
    for command in [&open, &delete] {
        rig.stop_daemon();
        // An engine connects in its first step, which this one never takes.
        let mut engine = Engine::open(rig.settings()).unwrap();
        let Next::Done(report) = engine.begin(command).unwrap() else {
            panic!("it asked Rex");
        };
        assert!(
            matches!(&report, HostReport::HostResult { result: HostResult::Failed { reason }, .. }
                if reason == "Rex is not connected"),
            "{report:?}"
        );
        drop(engine);
        rig.start_daemon();
        let report = rig.command_from_worker(command);
        assert!(
            matches!(
                report,
                HostReport::HostResult {
                    result: HostResult::Ok,
                    ..
                }
            ),
            "{report:?}"
        );
    }
    rig.wait("s", "the tab to end", || {
        rig.session("s", |s| s.ended()).then_some(())
    });
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_stopped_daemon_leaves_its_state_to_the_next_one_despite_open_connections() {
    let mut rig = Rig::scripted();
    let socket = onod::ipc::socket(&rig.settings().state);
    let _silent = UnixStream::connect(socket).unwrap();
    // Long enough to be accepted.
    rig.ono_ok(&["ls"]);
    rig.stop_daemon();
    Engine::open(rig.settings()).unwrap();
}

fn listed(rig: &Rig) -> Vec<SessionView> {
    rig.ono_ok(&["ls", "--all", "--json"])
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn repeated_host_commands_get_the_first_answer_even_after_the_session_is_forgotten() {
    let mut rig = Rig::scripted();
    let open = || Action::Open(Box::new(tab(&rig)));
    let ok = |session: &str| (session.to_owned(), HostResult::Ok);
    assert_eq!(command(&rig, "open-1", "s", open()), ok("s"));
    // The worker never got the answer and asks again, with a new session's ID.
    assert_eq!(command(&rig, "open-1", "other", open()), ok("s"));
    assert_eq!(listed(&rig).len(), 1);
    let missing = OpenTab {
        cwd: rig.file("nowhere"),
        ..tab(&rig)
    };
    let failed = command(&rig, "open-2", "t", Action::Open(Box::new(missing)));
    assert!(matches!(failed.1, HostResult::Failed { .. }));

    let erase = || Action::Delete { erase: true };
    assert_eq!(command(&rig, "erase-1", "s", erase()), ok("s"));
    rig.wait("s", "the tab to end", || {
        rig.session("s", |s| s.ended()).then_some(())
    });
    assert_eq!(listed(&rig).len(), 1, "until the worker has every event");
    for event in rig.events("s") {
        assert!(rig.with(|e| e.acknowledge("s", &event.id)));
    }
    assert_eq!(listed(&rig), []);
    rig.stop_daemon();
    rig.start_daemon();
    assert_eq!(command(&rig, "erase-1", "s", erase()), ok("s"));
    assert_eq!(
        command(&rig, "open-1", "s", Action::Open(Box::new(tab(&rig)))),
        ok("s")
    );
    assert_eq!(listed(&rig), [], "the old answer opens no tab");
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn doctor_tells_when_onod_or_the_hooks_are_missing() {
    let mut rig = Rig::scripted();
    let output = rig.ono_ok(&["doctor"]);
    assert!(output.contains("connected to Rex"), "{output}");
    rig.ono_ok(&["hooks", "remove", "--harness", "claude"]);
    rig.stop_daemon();
    let output = rig.ono(&["doctor"]);
    assert!(!output.status.success());
    let output = String::from_utf8(output.stdout).unwrap();
    assert!(output.contains("FAIL onod does not run"), "{output}");
    assert!(output.contains("FAIL no hooks are installed"), "{output}");
}

/// An open from before onod and Rex were started again.
fn lost_open(rig: &mut Rig, session: &str) {
    rig.stop_daemon();
    let state = rig.settings().state;
    let log = Log::open(state.join("sessions")).unwrap();
    let plan = Plan {
        harness: Harness::Claude,
        cwd: rig.file(""),
        config_dir: rig.config(),
        resumed_from: None,
        label: None,
        key: "key".into(),
        opened_as: ono_rex::OpenedAs::Tab,
        sent_ms: 0,
        instance: "an earlier one".into(),
        effort_only: false,
    };
    let mut requests = Requests::open(&state, &log).unwrap();
    requests
        .start(&format!("r-{session}"), session, plan)
        .unwrap();
    drop(log);
    rig.start_daemon();
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn an_open_that_rex_never_answered_is_listed_and_not_settled_lightly() {
    let mut rig = Rig::scripted();
    let known = rig.open();
    lost_open(&mut rig, "lost-one");
    let list = rig.ono_ok(&["ls"]);
    let line = list.lines().find(|l| l.starts_with("lost-one")).unwrap();
    assert!(line.contains("unanswered"), "{list}");
    for (args, error) in [
        (&["settle", "lost-one"][..], "usage"),
        (&["settle", "--no-tab"], "usage"),
        (&["settle", &known, "--no-tab"], "is unanswered"),
    ] {
        let output = rig.ono(args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        let text = String::from_utf8(output.stderr).unwrap();
        assert!(text.contains(error), "{args:?}: {text}");
    }
    assert!(rig.ono_ok(&["ls"]).contains("lost-one"));
}

#[test]
#[ignore = "takes two minutes, and needs rex"]
fn a_person_settles_an_open_after_seeing_every_other_tab_twice() {
    let mut rig = Rig::scripted();
    let known = rig.open();
    let own = rig.session(&known, |s| s.place().unwrap().tab.clone());
    lost_open(&mut rig, "lost-one");
    lost_open(&mut rig, "lost-two");
    lost_open(&mut rig, "lost-three");
    let call = |method: &str, args: serde_json::Value| -> serde_json::Value {
        let output = rig.rex(&["api", "call", method, &args.to_string()]);
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let group = call("session.create", serde_json::json!({"label":"mine"}));
    let open = || {
        call(
            "session.new_window",
            serde_json::json!({"session_id":group["session_id"],"layout":{"block":{
                "flavor":"com.superlogical.terminal.shell","options":{
                    "command":["/bin/sleep","600"],"shell":"none","login":false}}}}),
        )
    };
    let stray = open()["block_ids"][0].as_str().unwrap().to_owned();
    let settle = |session: &str, answer: &'static str| {
        let mut command = rig.command(&["settle", session, "--no-tab"]);
        let command = command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = command.stderr(Stdio::piped()).spawn().unwrap();
        let input = child.stdin.take().unwrap();
        (child, input, answer)
    };
    let running = [
        settle("lost-one", "no"),
        settle("lost-two", "yes"),
        settle("lost-three", "yes"),
    ];
    let mut outputs = vec![];
    for (n, (mut child, mut input, answer)) in running.into_iter().enumerate() {
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut text = String::new();
        // The second list is there once its heading is.
        while text.matches("These tabs belong to no session").count() < 2 {
            text += &lines.next().unwrap().unwrap();
            text += "\n";
        }
        if n == 2 {
            // Nobody was shown this one.
            open();
        }
        writeln!(input, "{answer}").unwrap();
        text.extend(lines.map(|l| l.unwrap() + "\n"));
        let output = child.wait_with_output().unwrap();
        assert_eq!(text.matches(&stray).count(), 2, "{text}");
        assert!(!text.contains(&own), "{text}");
        let error = String::from_utf8(output.stderr).unwrap();
        outputs.push((output.status.success(), error));
    }
    assert!(!outputs[0].0 && outputs[0].1.contains("nothing was settled"));
    assert!(outputs[1].0, "{outputs:?}");
    assert!(!outputs[2].0 && outputs[2].1.contains("another tab"));
    let list = rig.ono_ok(&["ls", "--all"]);
    for (session, listed) in [
        ("lost-one", true),
        ("lost-two", false),
        ("lost-three", true),
    ] {
        assert_eq!(list.contains(session), listed, "{session}: {list}");
    }
}
