//! Adoptions with a real Rex, and a worker that says what the test tells it to.
use super::{adoption::QUIT, labels::*, tests::*, *};

/// A shell in a tab of its own, in which a person has started an agent at rest.
fn by_hand(rig: &mut Rig, label: &str) -> String {
    let agent =
        "printf \"\\033]7501;state=idle:app=claude-code\\007\"; while :; do sleep 0.1; done";
    let launch = Launch {
        program: "/bin/sh".into(),
        args: vec![
            "-c".into(),
            format!("set -m\n/bin/sh -c '{agent}'\nexec sleep 60").into(),
        ],
        cwd: rig.state.clone(),
        env: BTreeMap::new(),
        env_remove: BTreeSet::new(),
        key: format!("open {label}"),
    };
    let old: BTreeSet<_> = rig.engine().tabs.values().cloned().collect();
    rig.person
        .driver
        .open("hand", Some(label), &launch)
        .unwrap();
    until(rig.engine(), "the agent", |e| {
        let mut new = e.tabs.values().filter(|id| !old.contains(*id));
        new.any(|id| e.log.session(id).unwrap().gate_open())
    });
    rig.settle();
    let mut new = rig.engine().tabs.values().filter(|id| !old.contains(*id));
    new.next().unwrap().clone()
}

fn adoption(id: &str, label: Option<&str>) -> HostCommand {
    let label = label.map(str::to_owned);
    command(id, "adopt", Action::Adopt { label })
}
/// None as long as onod cannot say.
fn answer(rig: &mut Rig, command: &HostCommand) -> Option<HostResult> {
    match rig.engine().begin(command).unwrap() {
        Next::Done(HostReport::HostResult { result, .. }) => Some(result),
        Next::Unknown => None,
        _ => panic!("an adoption asks nothing of Rex"),
    }
}
fn quit() -> Option<HostResult> {
    let reason = QUIT.into();
    Some(HostResult::Failed { reason })
}
fn kill(rig: &mut Rig, id: &str) {
    let agent = rig.engine().log.session(id).unwrap().by_hand().unwrap();
    let mut kill = std::process::Command::new("/bin/kill");
    kill.args(["-9", &agent.pid.to_string()]);
    assert!(kill.status().unwrap().success());
}
fn until_ended(rig: &mut Rig, id: &str) {
    until(rig.engine(), "the end", |e| {
        e.log.session(id).unwrap().ended()
    });
}
fn found(rig: &mut Rig) -> Vec<(String, Label)> {
    let found = rig.engine().found("mac").into_iter();
    found.map(|agent| (agent.session, agent.label)).collect()
}
fn hello(rig: &mut Rig, adopted: &[(&str, bool)]) {
    let adopted = adopted.iter().map(|(session, pending)| Adopted {
        session: (*session).to_owned(),
        pending: *pending,
    });
    let adopted: Vec<_> = adopted.collect();
    rig.engine().follow_hello(&adopted).unwrap();
}
fn role() -> Assignment {
    Assignment {
        role: Role::Orchestrator,
        project_id: None,
        project_name: None,
        instructions: "Keep builds green.".into(),
        revision: 1,
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn the_list_has_each_agent_that_nobody_adopted_and_what_its_tab_is_called_now() {
    let mut rig = Rig::new();
    let first = by_hand(&mut rig, "🔥 One");
    let second = by_hand(&mut rig, "Two");
    let mut expected = vec![
        (first.clone(), Some("🔥 One".into())),
        (second.clone(), Some("Two".into())),
    ];
    expected.sort();
    assert_eq!(found(&mut rig), expected);
    let folder = rig.state.canonicalize().unwrap();
    let folder = format!("file://mac{}", folder.display());
    let list = rig.engine().found("mac");
    assert!(
        list.iter()
            .all(|agent| agent.workspace.as_ref() == Some(&folder)),
        "{list:?}"
    );

    rig.rename(&first, Some("Mine"));
    rig.rename(&second, None);
    rig.settle();
    let mut expected = vec![(first.clone(), Some("Mine".into())), (second.clone(), None)];
    expected.sort();
    assert_eq!(found(&mut rig), expected);
    assert_eq!(rig.untaken(), [], "nobody has to hear of that");

    // HIDDEN_IS_NOT_GONE: whether its tab is there is not known.
    rig.start();
    assert_eq!(found(&mut rig), []);
    rig.settle();
    assert_eq!(found(&mut rig), expected);

    assert_eq!(
        answer(&mut rig, &adoption(&first, Some("Mine"))),
        Some(HostResult::Ok)
    );
    assert_eq!(found(&mut rig), [(second.clone(), None)]);
    kill(&mut rig, &second);
    until_ended(&mut rig, &second);
    assert_eq!(found(&mut rig), []);
}

/// (the label on the list, a name from the worker before the command, a rename by a
/// person in between, the tab afterwards)
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn an_adopted_tab_has_the_name_that_came_before_the_command_unless_a_person_was_later() {
    for (early, person, expected) in [
        (None, None, "Old"),
        (Some("Lead"), None, "Lead"),
        (None, Some("Mine"), "Mine"),
        (Some("Lead"), Some("Mine"), "Mine"),
    ] {
        let mut rig = Rig::new();
        let id = by_hand(&mut rig, "Old");
        if early.is_some() {
            rig.tell(&id, early, 0);
            rig.settle();
            assert_eq!(rig.label(&id).as_deref(), Some("Old"), "it is nobody's yet");
        }
        if person.is_some() {
            rig.rename(&id, person);
        }
        assert_eq!(
            answer(&mut rig, &adoption(&id, Some("Old"))),
            Some(HostResult::Ok)
        );
        assert!(rig.engine().early_names.is_empty());
        rig.settle();
        assert_eq!(rig.label(&id).as_deref(), Some(expected));
        let report = renamed(&id, 1, person);
        let reports: Vec<_> = person.map(|_| report).into_iter().collect();
        assert_eq!(rig.untaken(), reports);
        // It is all on file.
        rig.restart();
        assert_eq!(rig.untaken(), reports);
        rig.tell(&id, Some("Next"), u32::from(person.is_some()));
        rig.settle();
        assert_eq!(rig.label(&id).as_deref(), Some("Next"));
    }
}

/// ROLE_COMES_WITH_IT
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_role_that_comes_before_the_command_is_the_agents_only_from_the_line_on() {
    let mut rig = Rig::new();
    let id = by_hand(&mut rig, "Old");
    // No hook adds it: which tab one belongs to is only known after the first prompt.
    let role_on_file = |rig: &mut Rig| {
        let session = rig.engine().log.session(&id).unwrap();
        assert_eq!(session.context(&Moment::Prompt, true), None);
        serde_json::to_value(session).unwrap()["assignment"]["role"].clone()
    };
    rig.engine().assign(&id, role()).unwrap();
    assert!(role_on_file(&mut rig).is_null());
    assert_eq!(
        answer(&mut rig, &adoption(&id, Some("Old"))),
        Some(HostResult::Ok)
    );
    assert_eq!(role_on_file(&mut rig), "orchestrator");
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn there_is_no_answer_while_onod_has_not_read_the_tab() {
    for restarted in [false, true] {
        let mut rig = Rig::new();
        let id = by_hand(&mut rig, "Old");
        if restarted {
            rig.start();
        } else {
            rig.engine().disconnect(&io::Error::other("test")).unwrap();
        }
        let adopt = adoption(&id, Some("Old"));
        assert_eq!(answer(&mut rig, &adopt), None);
        assert!(!rig.engine().is_managed(&id));
        rig.settle();
        assert_eq!(answer(&mut rig, &adopt), Some(HostResult::Ok));
    }
}

/// GONE_IS_SAID
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn an_agent_that_quit_or_that_nobody_knows_is_not_adopted() {
    let mut rig = Rig::new();
    let id = by_hand(&mut rig, "Old");
    hello(&mut rig, &[]);
    let request = rig.engine().ask_to_adopt(&id, None, None).unwrap().unwrap();
    assert_eq!(rig.engine().drain_asks().len(), 1);
    assert_eq!(rig.engine().drain_asks(), [], "it is said once");
    rig.engine().adopt_result(&request, None);
    assert_eq!(
        rig.engine().asked(&request),
        None,
        "registered, but not adopted"
    );

    rig.tell(&id, Some("Lead"), 0);
    rig.engine().assign(&id, role()).unwrap();
    kill(&mut rig, &id);
    let agent = rig.engine().log.session(&id).unwrap().by_hand().unwrap();
    until(rig.engine(), "its process to end", |_| !agent.is_running());
    // onod has yet to find out: another agent could be there now.
    let adopt = adoption(&id, Some("Old"));
    let early = answer(&mut rig, &adopt);
    assert!(early.is_none() || early == quit(), "{early:?}");
    until_ended(&mut rig, &id);
    assert_eq!(answer(&mut rig, &adopt), quit());
    rig.engine().answered_command(&id);
    assert!(rig.engine().early.is_empty() && rig.engine().early_names.is_empty());
    assert_eq!(rig.engine().asked(&request), Some(Err(QUIT.into())));
    assert_eq!(answer(&mut rig, &adoption("nobody", None)), quit());
    assert!(rig.engine().ask_to_adopt(&id, None, None).unwrap().is_err());
}

/// LINE_IS_DRAWN_ONCE
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_repeated_command_changes_nothing_also_after_the_end() {
    let mut rig = Rig::new();
    let id = by_hand(&mut rig, "Old");
    let adopt = adoption(&id, Some("Old"));
    let events = |rig: &mut Rig| {
        let session = rig.engine().log.session(&id).unwrap();
        session.events().iter().cloned().collect::<Vec<_>>()
    };
    assert_eq!(answer(&mut rig, &adopt), Some(HostResult::Ok));
    let line = events(&mut rig);
    rig.restart();
    assert_eq!(answer(&mut rig, &adopt), Some(HostResult::Ok));
    assert_eq!(events(&mut rig)[..line.len()], line);
    kill(&mut rig, &id);
    until_ended(&mut rig, &id);
    let all = events(&mut rig);
    assert_eq!(answer(&mut rig, &adopt), Some(HostResult::Ok));
    assert_eq!(events(&mut rig), all);
    // The worker has it all, but may still repeat the command.
    for event in all {
        rig.engine().acknowledge(&id, &event.id).unwrap();
    }
    rig.engine().step().unwrap();
    assert_eq!(answer(&mut rig, &adopt), Some(HostResult::Ok));
    // After that nobody needs its file.
    let later = rig.engine().clock.awake_ms() + 120_000;
    rig.engine().forget_the_ended(later).unwrap();
    assert!(!rig.engine().known(&id));
    rig.stop();
    let sessions = std::fs::read_dir(rig.state.join("sessions")).unwrap();
    let names = sessions.map(|entry| entry.unwrap().file_name());
    let names: Vec<_> = names
        .filter(|n| n.to_string_lossy().ends_with(".session"))
        .collect();
    assert_eq!(names, Vec::<OsString>::new());
}

/// WORKER_SAYS_WHAT_IT_HAS
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn onod_follows_what_the_worker_says_it_has() {
    let mut rig = Rig::new();
    let id = by_hand(&mut rig, "Old");
    let list = [(id.clone(), Some("Old".to_owned()))];
    hello(&mut rig, &[]);
    assert_eq!(found(&mut rig), list);

    // The command is on its way, so nothing changes yet.
    hello(&mut rig, &[(&id, true)]);
    assert!(!rig.engine().is_managed(&id));
    assert_eq!(
        answer(&mut rig, &adoption(&id, Some("Old"))),
        Some(HostResult::Ok)
    );
    rig.engine().assign(&id, role()).unwrap();
    for pending in [true, false] {
        let line = rig.engine().log.session(&id).unwrap().line();
        hello(&mut rig, &[(&id, pending)]);
        assert!(rig.engine().is_managed(&id));
        assert_eq!(rig.engine().log.session(&id).unwrap().line(), line);
    }

    // Another account, and then the first one again.
    hello(&mut rig, &[]);
    assert!(!rig.engine().is_managed(&id));
    let session = rig.engine().log.session(&id).unwrap();
    let file = serde_json::to_value(session).unwrap();
    assert!(file["assignment"].is_null(), "the role was that account's");
    rig.settle();
    assert_eq!(found(&mut rig), list);
    rig.rename(&id, Some("Mine"));
    rig.settle();
    assert_eq!(rig.untaken(), []);
    let line = rig.engine().log.session(&id).unwrap().line();
    hello(&mut rig, &[(&id, false)]);
    assert!(rig.engine().is_managed(&id));
    assert_eq!(rig.engine().log.session(&id).unwrap().line(), line);
    assert_eq!(found(&mut rig), []);
    rig.tell(&id, Some("Old"), 3);
    rig.settle();
    assert_eq!(rig.label(&id).as_deref(), Some("Old"));

    // One that has ended is not found again.
    kill(&mut rig, &id);
    until_ended(&mut rig, &id);
    hello(&mut rig, &[]);
    assert_eq!(found(&mut rig), []);
    assert!(rig.engine().is_managed(&id));
}
