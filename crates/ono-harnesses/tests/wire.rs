use ono_harnesses::event::*;
use serde::{Serialize, de::DeserializeOwned};
use std::fmt::Debug;

fn round_trip<T: Serialize + DeserializeOwned + Debug + PartialEq>(value: T) -> String {
    let wire = serde_json::to_string(&value).unwrap();
    assert_eq!(serde_json::from_str::<T>(&wire).unwrap(), value);
    wire
}

#[test]
fn lifecycle_preserves_record_and_exit_evidence() {
    for event in [
        Lifecycle::Ready,
        Lifecycle::Working,
        Lifecycle::Blocked {
            on: "question".into(),
            record: Some("startup/hooks".into()),
        },
        Lifecycle::Unblocked { record: None },
        Lifecycle::TurnEnded {
            turn: "t".into(),
            outcome: Outcome::Unknown,
            subagents: Subagents::Unknown,
            asked: false,
        },
        Lifecycle::Ended {
            reason: EndReason::HostRebooted,
            stranded: true,
            evidence: None,
        },
    ] {
        let reboot = matches!(event, Lifecycle::Ended { .. });
        let wire = round_trip(Event {
            id: "ev1".into(),
            session: "s1".into(),
            sequence: 7,
            event,
        });
        if reboot {
            assert!(wire.contains(r#""reason":"host_rebooted""#));
        }
    }
}

#[test]
fn assignment_uses_worker_field_names() {
    let wire = round_trip(Assignment {
        role: Role::Coordinator,
        project_id: Some("p1".into()),
        project_name: Some("Ono".into()),
        instructions: "Review".into(),
        revision: 2,
    });
    assert!(wire.contains(r#""projectId":"p1""#));
    assert!(wire.contains(r#""projectName":"Ono""#));
}

#[test]
fn final_unconfirmed_and_in_progress_are_distinct() {
    let pending = round_trip(DeliveryResult::Busy {
        state: BusyState::Typing,
    });
    let abandoned = round_trip(DeliveryResult::Busy {
        state: BusyState::Unconfirmed,
    });
    assert_ne!(pending, abandoned);
    assert!(abandoned.contains(r#""state":"unconfirmed""#));
}

#[test]
fn delayed_controls_must_identify_the_attempt() {
    let settle = Settle {
        message: "m".into(),
        session: "s".into(),
        attempt: "a".into(),
        action: SettleAction::Release,
    };
    round_trip(Clear::Attempt(AttemptKey {
        session: settle.session.clone(),
        attempt: settle.attempt.clone(),
    }));
    round_trip(settle);
    assert!(serde_json::from_str::<Clear>(r#"{"session":"s"}"#).is_err());
    assert!(
        serde_json::from_str::<Settle>(r#"{"session":"s","message":"m","action":"release"}"#)
            .is_err()
    );
}

#[test]
fn host_acknowledgements_keep_attempt_and_gate_after_mail_leaves() {
    let key = Unresolved {
        message: "m".into(),
        session: "s".into(),
        attempt: "a".into(),
    };
    let tab = AttemptKey {
        session: key.session.clone(),
        attempt: key.attempt.clone(),
    };
    for report in [
        HostReport::Settled {
            key: key.clone(),
            gate_open: false,
        },
        HostReport::Confirmed {
            key,
            gate_open: false,
        },
        HostReport::Cleared {
            key: Clear::Attempt(tab.clone()),
            gate_open: true,
        },
    ] {
        assert!(round_trip(report).contains(r#""gateOpen":"#));
    }
    for hold in [
        TabHold::Submitted { key: tab.clone() },
        TabHold::Dirty { key: tab.clone() },
        TabHold::Freed {
            key: Clear::Attempt(tab),
        },
    ] {
        round_trip(HostReport::TabHold { hold });
    }
    assert!(
        serde_json::from_str::<HostReport>(
            r#"{"type":"tab_hold","key":{"session":"s"},"state":"submitted"}"#
        )
        .is_err()
    );
}

#[test]
fn failed_open_names_the_new_session_and_request() {
    round_trip(HostReport::HostResult {
        request: "wake-1".into(),
        session: "new".into(),
        result: HostResult::Failed {
            reason: "Rex refused the open".into(),
        },
    });
    assert!(
        serde_json::from_str::<HostReport>(
            r#"{"type":"host_result","request":"wake-1","result":{"type":"ok"}}"#
        )
        .is_err()
    );
}

#[test]
fn clear_rejects_ambiguous_attempt_and_turn() {
    assert!(
        serde_json::from_str::<Clear>(r#"{"session":"s","attempt":"a","turn":"t"}"#).is_err(),
        "a clear must never name both an attempt and a turn"
    );
}

#[test]
fn held_composer_and_stop_name_the_turn() {
    let stop = Stop {
        session: "s".into(),
        turn: "working-1".into(),
    };
    assert_eq!(
        round_trip(Clear::Turn(stop.clone())),
        round_trip(stop.clone())
    );
    round_trip(HostReport::TabHold {
        hold: TabHold::Held { key: stop.clone() },
    });
    round_trip(HostReport::Cleared {
        key: Clear::Turn(stop.clone()),
        gate_open: true,
    });
    assert_eq!(round_trip(BusyState::Held), r#""held""#);
    for result in [
        StopResult::Requested,
        StopResult::AlreadyOver,
        StopResult::Blocked,
        StopResult::Unavailable,
    ] {
        round_trip(HostReport::StopResult {
            stop: stop.clone(),
            result,
        });
    }
    assert!(
        serde_json::from_str::<HostReport>(
            r#"{"type":"tab_hold","state":"held","key":{"session":"s","attempt":"a"}}"#
        )
        .is_err()
    );
}

#[test]
fn unknown_subagents_are_distinct_from_zero_and_finished() {
    assert_eq!(round_trip(Subagents::Count(0)), "0");
    assert_eq!(round_trip(Subagents::Unknown), r#""unknown""#);
    let turn = "working-1".to_owned();
    round_trip(Lifecycle::TurnEnded {
        turn: turn.clone(),
        outcome: Outcome::Completed,
        subagents: Subagents::Count(2),
        asked: true,
    });
    for outcome in [SubagentOutcome::Finished, SubagentOutcome::Unknown] {
        let wire = round_trip(Lifecycle::SubagentsEnded {
            turn: turn.clone(),
            outcome,
        });
        assert!(wire.contains(r#""type":"subagents_ended""#));
    }
    for evidence in [
        ExitEvidence::ExitCode(129),
        ExitEvidence::Signal("hangup".into()),
    ] {
        round_trip(Lifecycle::Ended {
            reason: EndReason::Normal,
            stranded: true,
            evidence: Some(evidence),
        });
    }
}
